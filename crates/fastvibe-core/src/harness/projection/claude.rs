use super::super::protocol::string;
use super::*;
impl Projector {
    fn todo_result(
        &mut self,
        s: &Scope,
        tool: &ToolView,
        result: &Value,
        out: &mut Vec<AgentEvent>,
    ) {
        let mut changed = false;
        let tasks = match tool.name.as_str() {
            "TaskCreate" | "TaskGet" => vec![&result["task"]],
            "TaskList" => result["tasks"]
                .as_array()
                .map(|a| a.iter().collect())
                .unwrap_or_default(),
            _ => vec![],
        };
        for value in tasks {
            if let Some(id) = value["id"].as_str() {
                let mut t = self.task(s, id);
                t.kind = Some("todo".into());
                t.title = string(&value["subject"]);
                if let Some(description) = string(&value["description"]) {
                    t.description = Some(description);
                }
                if let Some(status) = value["status"].as_str() {
                    t.state = task_state(status);
                } else if tool.name == "TaskCreate" {
                    t.state = TaskState::Pending;
                }
                if let Some(owner) = string(&value["owner"]) {
                    t.owner = Some(owner);
                }
                if let Some(a) = value["blocks"].as_array() {
                    t.blocks = a
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect();
                }
                if let Some(a) = value["blockedBy"].as_array() {
                    t.blocked_by = a
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect();
                }
                self.push(s, Change::Task(Box::new(t)), out);
                changed = true;
            }
        }
        if tool.name == "TaskUpdate"
            && result["success"] == true
            && let Some(id) = result["taskId"].as_str()
        {
            let mut t = self.task(s, id);
            let input = tool.input.as_ref().unwrap_or(&Value::Null);
            t.kind = Some("todo".into());
            if let Some(title) = string(&input["subject"]) {
                t.title = Some(title);
            }
            if let Some(description) = string(&input["description"]) {
                t.description = Some(description);
            }
            if let Some(owner) = string(&input["owner"]) {
                t.owner = Some(owner);
            }
            if let Some(status) = result["statusChange"]["to"]
                .as_str()
                .or(input["status"].as_str())
            {
                t.state = task_state(status);
            }
            for (key, target) in [
                ("addBlocks", &mut t.blocks),
                ("addBlockedBy", &mut t.blocked_by),
            ] {
                for id in input[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if !target.iter().any(|v| v == id) {
                        target.push(id.into());
                    }
                }
            }
            self.push(s, Change::Task(Box::new(t)), out);
            changed = true;
        }
        if changed {
            let entries = self
                .state
                .tasks
                .iter()
                .filter(|t| {
                    t.scope.same_owner(s)
                        && t.value.kind.as_deref() == Some("todo")
                        && t.value.state != TaskState::Deleted
                })
                .map(|t| PlanEntry {
                    content: t
                        .value
                        .title
                        .clone()
                        .or_else(|| t.value.description.clone())
                        .unwrap_or_else(|| t.value.id.clone()),
                    priority: None,
                    status: match t.value.state {
                        TaskState::Completed => "completed",
                        TaskState::Running => "in_progress",
                        _ => "pending",
                    }
                    .into(),
                })
                .collect();
            self.push(
                s,
                Change::Plan(PlanView {
                    id: "tasks".into(),
                    entries,
                    kind: Some(PlanKind::Checklist),
                    ..Default::default()
                }),
                out,
            );
        }
    }
    /// Some transports publish the final answer only in the result. Others echo
    /// the last assistant message there, including text split over several blocks.
    pub(crate) fn result_text(&mut self, scope: &Scope, text: &str, out: &mut Vec<AgentEvent>) {
        let mut messages = self
            .state
            .messages
            .iter()
            .rev()
            .filter(|m| m.scope.same_owner(scope) && m.value.role == Role::Assistant);
        let latest = messages.next();
        let mut key = "result-text".to_owned();
        let mut owner = scope.clone();
        if let Some(last) = latest {
            let same_message = messages.take_while(|m| {
                last.scope.message_id.is_some() && m.scope.message_id == last.scope.message_id
            });
            let mut group: Vec<_> = std::iter::once(last)
                .chain(same_message)
                .filter(|m| {
                    m.value
                        .blocks
                        .iter()
                        .any(|b| matches!(b, ContentBlock::Text { .. }))
                })
                .collect();
            group.reverse();
            let blocks: Vec<_> = group
                .iter()
                .flat_map(|m| &m.value.blocks)
                .filter_map(|b| match b {
                    ContentBlock::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let matches_group = ["", "\n", "\n\n"]
                .iter()
                .any(|sep| blocks.join(sep).trim() == text.trim());
            let matches_tail = blocks.last().is_some_and(|b| b.trim() == text.trim());
            if matches_group || matches_tail {
                let start = if matches_group { 0 } else { group.len() - 1 };
                let updates: Vec<_> = group[start..]
                    .iter()
                    .filter(|m| m.value.phase != Some(MessagePhase::FinalAnswer))
                    .map(|m| (m.scope.clone(), m.value.clone()))
                    .collect();
                for (scope, mut msg) in updates {
                    msg.phase = Some(MessagePhase::FinalAnswer);
                    msg.final_ = true;
                    msg.state = RunState::Completed;
                    self.push(&scope, Change::Message(msg), out);
                }
                return;
            }
            if let [ContentBlock::Text { text: partial, .. }] = last.value.blocks.as_slice()
                && !last.value.final_
                && text.starts_with(partial.as_str())
            {
                key = last.value.id.clone();
                owner = last.scope.clone();
            } else {
                owner.message_id = None;
            }
        }
        self.push(
            &owner,
            Change::Message(MessageView {
                phase: Some(MessagePhase::FinalAnswer),
                id: key,
                role: Role::Assistant,
                blocks: vec![ContentBlock::text(text)],
                state: RunState::Completed,
                final_: true,
            }),
            out,
        );
    }

    pub(crate) fn claude_tool_summary(&mut self, frame: &ProtocolEvent, out: &mut Vec<AgentEvent>) {
        let payload = &frame.payload;
        let Some(label) = payload["summary"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        for id in payload["preceding_tool_use_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let owner = &frame.scope;
            let candidates = self.state.tools.iter().filter(|t| {
                t.value.id == id
                    && owner
                        .session_id
                        .as_ref()
                        .is_none_or(|s| t.scope.session_id.as_ref() == Some(s))
            });
            let tool = candidates
                .clone()
                .find(|t| t.scope.same_owner(owner))
                .or_else(|| {
                    // Summaries can be sent outside the nested stream. Route by the
                    // referenced call when its owner is unambiguous.
                    if owner.distinct_agent().is_some() || owner.parent_tool_use_id.is_some() {
                        return None;
                    }
                    let mut candidates = candidates;
                    candidates.next().filter(|_| candidates.next().is_none())
                });
            if let Some(tool) = tool.filter(|t| t.value.group_label.as_deref() != Some(label)) {
                let scope = tool.scope.clone();
                self.push(
                    &scope,
                    Change::ToolSummary {
                        id: id.into(),
                        text: label.into(),
                    },
                    out,
                );
            }
        }
    }

    pub(super) fn claude(
        &mut self,
        w: &ProtocolEvent,
        first_block: usize,
        out: &mut Vec<AgentEvent>,
    ) {
        let v = &w.payload;
        let s = &w.scope;
        match w.name.as_str() {
            "tool_use_summary" => self.claude_tool_summary(w, out),
            "system/elicitation_complete" => {
                if let (Some(server), Some(page_id)) =
                    (string(&v["mcp_server_name"]), string(&v["elicitation_id"]))
                {
                    self.push(s, Change::FormPageCompleted { server, page_id }, out);
                }
            }
            "assistant" | "user" => {
                let msgid = v["message"]["id"]
                    .as_str()
                    .or(v["uuid"].as_str())
                    .or(s.message_id.as_deref())
                    .unwrap_or("message");
                for (offset, b) in v["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .enumerate()
                {
                    let ix = first_block + offset;
                    let typ = b["type"].as_str().unwrap_or("");
                    let id = b["id"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{msgid}-{ix}"));
                    if matches!(typ, "tool_use" | "server_tool_use") {
                        let mut t = self.tool(s, &id);
                        t.input = Some(b["input"].clone());
                        t.name = b["name"].as_str().unwrap_or("").into();
                        t.kind = match t.name.as_str() {
                            "Bash" => ToolKind::Command,
                            "Read" => ToolKind::Read,
                            "LS" => ToolKind::ListFiles,
                            "Edit" | "Write" | "MultiEdit" => ToolKind::FileChange,
                            "Agent" | "Task" => ToolKind::Agent,
                            n if n.starts_with("mcp__") => ToolKind::Mcp,
                            "WebSearch" | "web_search" | "Grep" | "Glob" => ToolKind::Search,
                            "WebFetch" | "web_fetch" => ToolKind::Fetch,
                            _ => ToolKind::Other,
                        };
                        if t.kind == ToolKind::Command {
                            t.command = string(&b["input"]["command"]);
                            t.cwd = string(&b["input"]["cwd"]);
                        }
                        if t.kind == ToolKind::FileChange {
                            t.files = claude_files(&b["input"], t.name == "Write");
                        }
                        if t.kind == ToolKind::Mcp {
                            t.server = t
                                .name
                                .strip_prefix("mcp__")
                                .and_then(|s| s.split("__").next())
                                .map(str::to_owned);
                        }
                        self.push(s, Change::Tool(Box::new(t)), out);
                    } else if typ == "tool_result" || typ.ends_with("_tool_result") {
                        if let Some(id) = b["tool_use_id"].as_str() {
                            let mut t = self.tool(s, id);
                            t.set_result_blocks(&b["content"], blocks(&b["content"]));
                            let r = &v["tool_use_result"];
                            t.stdout = string(&r["stdout"]);
                            t.stderr = string(&r["stderr"]);
                            t.exit_code = r["exitCode"]
                                .as_i64()
                                .or(r["exit_code"].as_i64())
                                .or(t.exit_code);
                            t.duration_ms = r["durationMs"]
                                .as_u64()
                                .or(r["duration_ms"].as_u64())
                                .or(t.duration_ms);
                            if b["is_error"] != true {
                                if t.kind == ToolKind::Read
                                    && let Some(read) = ReadResult::from_frame(v)
                                {
                                    read.apply(&mut t);
                                }
                                self.todo_result(s, &t, &v["tool_use_result"], out);
                            }
                            self.push(s, Change::Tool(Box::new(t)), out);
                        }
                    } else if v["type"] == "assistant" || !matches!(typ, "text" | "thinking") {
                        let state = if v["aborted"] == true {
                            RunState::Interrupted
                        } else {
                            RunState::Completed
                        };
                        let mut content = blocks(b);
                        if let Some(old) = self
                            .state
                            .messages
                            .iter()
                            .find(|m| m.scope.same_owner(s) && m.value.id == id)
                            && let (
                                Some(ContentBlock::Thinking {
                                    signature: Some(sig),
                                    ..
                                }),
                                Some(ContentBlock::Thinking {
                                    signature: None,
                                    text,
                                }),
                            ) = (old.value.blocks.first(), content.first_mut())
                        {
                            content[0] = ContentBlock::Thinking {
                                text: text.clone(),
                                signature: Some(sig.clone()),
                            };
                        }
                        if b.get("citations").is_none()
                            && let Some(old) = self
                                .state
                                .messages
                                .iter()
                                .find(|m| m.scope.same_owner(s) && m.value.id == id)
                            && let (
                                Some(ContentBlock::Text { citations, .. }),
                                Some(ContentBlock::Text {
                                    citations: target, ..
                                }),
                            ) = (old.value.blocks.first(), content.first_mut())
                        {
                            *target = citations.clone();
                        }
                        self.push(
                            s,
                            Change::Message(MessageView {
                                phase: None,
                                id,
                                role: if v["type"] == "user" {
                                    Role::User
                                } else {
                                    Role::Assistant
                                },
                                blocks: content,
                                state,
                                final_: true,
                            }),
                            out,
                        );
                    }
                }
                if v["message"]["usage"].is_object() {
                    let mut u = usage_view(
                        format!("message:{msgid}"),
                        UsageScope::Message,
                        &v["message"]["usage"],
                    );
                    u.model = string(&v["message"]["model"]);
                    self.push(s, Change::Usage(u), out);
                }
            }
            "stream_event" => {
                let e = &v["event"];
                let msg = s.message_id.as_deref().unwrap_or("message");
                let ix = e["index"].as_u64().unwrap_or(0);
                let id = format!("{msg}-{ix}");
                if e["type"] == "content_block_start"
                    && !matches!(
                        e["content_block"]["type"].as_str(),
                        Some("text" | "thinking" | "tool_use" | "server_tool_use")
                    )
                {
                    self.push(
                        s,
                        Change::Message(MessageView {
                            phase: None,
                            id: id.clone(),
                            role: Role::Assistant,
                            blocks: blocks(&e["content_block"]),
                            state: RunState::Running,
                            final_: false,
                        }),
                        out,
                    );
                }
                if e["type"] == "content_block_delta"
                    && let Some(old) = self
                        .state
                        .messages
                        .iter()
                        .find(|m| m.scope.same_owner(s) && m.value.id == id)
                {
                    let mut m = old.value.clone();
                    match e["delta"]["type"].as_str() {
                        Some("signature_delta") => {
                            if let Some(ContentBlock::Thinking { signature, .. }) =
                                m.blocks.first_mut()
                            {
                                *signature = string(&e["delta"]["signature"]);
                            }
                        }
                        Some("citations_delta") => {
                            if let Some(ContentBlock::Text { citations, .. }) = m.blocks.first_mut()
                            {
                                citations.push(citation(&e["delta"]["citation"]));
                            }
                        }
                        _ => return,
                    }
                    self.push(s, Change::Message(m), out);
                }
                let u = if e["type"] == "message_start" {
                    &e["message"]["usage"]
                } else {
                    &e["usage"]
                };
                if u.is_object() {
                    let key = format!("message:{msg}");
                    let mut view = self
                        .state
                        .usage
                        .iter()
                        .find(|u| u.scope.same_owner(s) && u.value.id == key)
                        .map(|u| u.value.clone())
                        .unwrap_or_else(|| usage_view(key, UsageScope::Message, u));
                    let incoming = token_usage(u);
                    merge_tokens(&mut view.tokens, incoming);
                    if let Some(model) = string(&e["message"]["model"]) {
                        view.model = Some(model);
                    }
                    self.push(s, Change::Usage(view), out);
                }
            }
            "tool_progress" => {
                if let Some(id) = v["tool_use_id"].as_str() {
                    let mut t = self.tool(s, id);
                    t.progress = Some(Progress {
                        elapsed_ms: v["elapsed_time_seconds"]
                            .as_f64()
                            .map(|s| (s * 1000.0) as u64),
                        ..Default::default()
                    });
                    self.push(s, Change::Tool(Box::new(t)), out);
                }
            }
            "system/task_started"
            | "system/task_progress"
            | "system/task_notification"
            | "system/task_updated" => {
                if let Some(id) = v["task_id"].as_str() {
                    let mut t = self.task(s, id);
                    let p = if w.name == "system/task_updated" {
                        &v["patch"]
                    } else {
                        v
                    };
                    if let Some(status) = p["status"].as_str() {
                        t.state = task_state(status);
                    } else if w.name == "system/task_started" {
                        t.state = TaskState::Running;
                    }
                    macro_rules! field {
                        ($target:ident,$key:literal) => {
                            if let Some(value) = string(&p[$key]) {
                                t.$target = Some(value);
                            }
                        };
                    }
                    field!(description, "description");
                    field!(summary, "summary");
                    field!(error, "error");
                    field!(output_file, "output_file");
                    field!(kind, "task_type");
                    field!(parent_id, "parent_task_id");
                    field!(tool_id, "tool_use_id");
                    if p["is_backgrounded"].is_boolean() {
                        t.background = p["is_backgrounded"].as_bool();
                    }
                    t.agent_id = Some(id.into());
                    if p["usage"].is_object() {
                        t.usage = Some(token_usage(&p["usage"]));
                        t.duration_ms = p["usage"]["duration_ms"].as_u64();
                    }
                    t.progress = Some(Progress {
                        message: string(&p["summary"]).or_else(|| string(&p["description"])),
                        elapsed_ms: t.duration_ms,
                        ..Default::default()
                    });
                    self.push(s, Change::Task(Box::new(t)), out);
                }
            }
            "system/background_tasks_changed" => {
                for t in v["tasks"].as_array().into_iter().flatten() {
                    if let Some(id) = t["task_id"].as_str() {
                        let mut task = self.task(s, id);
                        task.background = Some(true);
                        task.description = string(&t["description"]);
                        task.parent_id = string(&t["parent_task_id"]);
                        task.kind = string(&t["task_type"]);
                        self.push(s, Change::Task(Box::new(task)), out);
                    }
                }
            }
            "system/hook_started" | "system/hook_progress" | "system/hook_response" => self.push(
                s,
                Change::Activity(Activity {
                    id: v["hook_id"].as_str().unwrap_or("hook").into(),
                    kind: "hook".into(),
                    title: v["hook_name"].as_str().unwrap_or("Hook").into(),
                    state: if w.name == "system/hook_response" {
                        task_state(v["outcome"].as_str().unwrap_or(""))
                    } else {
                        TaskState::Running
                    },
                    detail: string(&v["output"]),
                    progress: None,
                }),
                out,
            ),
            "system/compact_boundary" | "system/status" => {
                if w.name == "system/status"
                    && v["status"] != "compacting"
                    && v["compact_result"].is_null()
                {
                    return;
                }
                let m = &v["compact_metadata"];
                self.push(
                    s,
                    Change::Compaction(CompactionView {
                        state: if v["status"] == "compacting" {
                            TaskState::Running
                        } else if v["compact_result"] == "failed" {
                            TaskState::Failed
                        } else {
                            TaskState::Completed
                        },
                        trigger: string(&m["trigger"]),
                        before_tokens: m["pre_tokens"].as_u64(),
                        after_tokens: m["post_tokens"].as_u64(),
                        duration_ms: m["duration_ms"].as_u64(),
                        summary: string(&v["summary"]),
                        error: string(&v["compact_error"]),
                    }),
                    out,
                );
            }
            "rate_limit_event" => {
                let r = &v["rate_limit_info"];
                self.push(
                    s,
                    Change::RateLimits(vec![RateLimit {
                        pool: None,
                        id: r["rateLimitType"].as_str().unwrap_or("default").into(),
                        label: None,
                        used_percent: r["utilization"].as_f64().map(|n| n * 100.0),
                        resets_at: r["resetsAt"].as_f64(),
                        window_minutes: None,
                        status: string(&r["status"]),
                    }]),
                    out,
                );
            }
            "result" => {
                if v["subtype"] == "success"
                    && v["is_error"] != true
                    && let Some(text) = v["result"].as_str().filter(|s| !s.trim().is_empty())
                {
                    self.result_text(s, text, out);
                }
                let mut u = usage_view("turn".into(), UsageScope::Turn, &v["usage"]);
                u.cost_usd = v["total_cost_usd"].as_f64();
                u.duration_ms = v["duration_ms"].as_u64();
                self.push(s, Change::Usage(u), out);
                if let Some(models) = v["modelUsage"].as_object() {
                    for (name, v) in models {
                        let mut u = usage_view(format!("model:{name}"), UsageScope::Model, v);
                        u.model = Some(name.clone());
                        u.context_window = v["contextWindow"].as_u64();
                        u.max_output_tokens = v["maxOutputTokens"].as_u64();
                        u.cost_usd = v["costUSD"].as_f64();
                        self.push(s, Change::Usage(u), out);
                    }
                }
                if !v["structured_output"].is_null() {
                    self.push(
                        s,
                        Change::Message(MessageView {
                            phase: None,
                            id: "structured-output".into(),
                            role: Role::Assistant,
                            blocks: vec![ContentBlock::Structured(v["structured_output"].clone())],
                            state: RunState::Completed,
                            final_: true,
                        }),
                        out,
                    );
                }
            }
            _ => {}
        }
    }
}
fn merge_tokens(a: &mut TokenUsage, b: TokenUsage) {
    if b.input.is_some() {
        a.input = b.input;
    }
    if b.output.is_some() {
        a.output = b.output;
    }
    if b.reasoning.is_some() {
        a.reasoning = b.reasoning;
    }
    if b.cache_read.is_some() {
        a.cache_read = b.cache_read;
    }
    if b.cache_write.is_some() {
        a.cache_write = b.cache_write;
    }
    if b.total.is_some() {
        a.total = b.total;
    }
}
pub(in crate::harness) fn claude_files(input: &Value, write: bool) -> Vec<FileChange> {
    let Some(path) = string(&input["file_path"]) else {
        return vec![];
    };
    if let Some(edits) = input["edits"].as_array() {
        edits
            .iter()
            .map(|edit| claude_file(path.clone(), edit, false))
            .collect()
    } else {
        vec![claude_file(path, input, write)]
    }
}

fn claude_file(path: String, v: &Value, write: bool) -> FileChange {
    FileChange {
        path,
        old_path: None,
        kind: FileChangeKind::Update,
        diff: None,
        before: string(&v["old_string"]),
        after: if write {
            string(&v["content"])
        } else {
            string(&v["new_string"])
        },
    }
}
