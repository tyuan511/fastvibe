use super::super::protocol::string;
use super::*;
impl Projector {
    pub(in crate::harness) fn codex_message(
        &mut self,
        wire: &ProtocolEvent,
        changed_only: bool,
        out: &mut Vec<AgentEvent>,
    ) {
        let item = &wire.payload["params"]["item"];
        let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) else {
            return;
        };
        let previous = self
            .state
            .messages
            .iter()
            .find(|m| m.scope.same_owner(&wire.scope) && m.value.id == id);
        let phase = serde_json::from_value::<MessagePhase>(item["phase"].clone())
            .ok()
            .or_else(|| previous.and_then(|m| m.value.phase));
        let previous_text = previous.and_then(|m| match m.value.blocks.as_slice() {
            [ContentBlock::Text { text, citations }] => Some((text.as_str(), citations.as_slice())),
            _ => None,
        });
        let citations = match item["memoryCitation"]["entries"].as_array() {
            Some(entries) => entries
                .iter()
                .filter_map(|entry| {
                    let path = entry["path"].as_str()?;
                    let start = entry["lineStart"].as_u64();
                    let end = entry["lineEnd"].as_u64();
                    let title = match (start, end) {
                        (Some(a), Some(b)) if a != b => format!("{path}:{a}–{b}"),
                        (Some(a), _) => format!("{path}:{a}"),
                        _ => path.to_owned(),
                    };
                    Some(Citation {
                        title: Some(title),
                        text: string(&entry["note"]),
                        start,
                        end,
                        ..Default::default()
                    })
                })
                .collect(),
            None => previous_text.map_or_else(Vec::new, |(_, citations)| citations.to_vec()),
        };
        // Some item snapshots carry only a phase or completion marker. Text already
        // delivered by this item's deltas still belongs to the same assistant reply.
        let snapshot = crate::harness::codex::agent_text(item);
        let text = if snapshot.is_empty() {
            previous_text
                .map(|(text, _)| text)
                .unwrap_or_default()
                .to_owned()
        } else {
            snapshot.into_owned()
        };
        let done = wire.name == "item/completed";
        let message = MessageView {
            phase,
            id: id.into(),
            role: Role::Assistant,
            blocks: vec![ContentBlock::Text { text, citations }],
            state: if done {
                RunState::Completed
            } else {
                RunState::Running
            },
            final_: done,
        };
        if !changed_only || previous.is_none_or(|m| m.value != message) {
            self.push(&wire.scope, Change::Message(message), out);
        }
        if wire.scope.is_root(self.state.remote_session_id.as_deref())
            && let Some(request) = crate::harness::codex::followup_question(item, &wire.scope)
            && (!changed_only
                || !self
                    .state
                    .interactions
                    .iter()
                    .any(|i| i.scope.same_owner(&wire.scope) && i.value == request))
        {
            self.push(&wire.scope, Change::Interaction(request), out);
        }
    }
    pub(super) fn codex(&mut self, w: &ProtocolEvent, out: &mut Vec<AgentEvent>) {
        let p = &w.payload["params"];
        let s = &w.scope;
        match w.name.as_str() {
            "thread/compacted" | "item/started" | "item/completed"
                if w.name == "thread/compacted" || p["item"]["type"] == "contextCompaction" =>
            {
                self.push(
                    s,
                    Change::Compaction(CompactionView {
                        state: if w.name == "item/started" {
                            TaskState::Running
                        } else {
                            TaskState::Completed
                        },
                        trigger: None,
                        before_tokens: None,
                        after_tokens: None,
                        duration_ms: None,
                        summary: string(&p["summary"]).or_else(|| string(&p["item"]["summary"])),
                        error: None,
                    }),
                    out,
                );
            }
            "item/started" | "item/completed" => {
                let i = &p["item"];
                let Some(id) = i["id"].as_str() else {
                    return;
                };
                let kind = i["type"].as_str().unwrap_or("");
                if self
                    .state
                    .tools
                    .iter()
                    .any(|t| t.scope.same_owner(s) && t.value.id == id)
                {
                    let mut t = self.tool(s, id);
                    t.kind = match kind {
                        "commandExecution"
                            if i["commandActions"].is_null()
                                && matches!(
                                    t.kind,
                                    ToolKind::Read | ToolKind::ListFiles | ToolKind::Search
                                ) =>
                        {
                            t.kind
                        }
                        "commandExecution" => ToolKind::Command,
                        "fileChange" => ToolKind::FileChange,
                        "mcpToolCall" => ToolKind::Mcp,
                        "collabAgentToolCall" => ToolKind::Agent,
                        "webSearch" if t.page_url().is_some() => ToolKind::Fetch,
                        "webSearch" => ToolKind::Search,
                        "imageView" | "imageGeneration" => ToolKind::Image,
                        _ => ToolKind::Other,
                    };
                    if let Some(value) = string(&i["command"]) {
                        t.command = Some(value);
                    }
                    if let Some(value) = string(&i["cwd"]) {
                        t.cwd = Some(value);
                    }
                    if let Some(value) = string(&i["processId"]) {
                        t.process_id = Some(value);
                    }
                    t.exit_code = i["exitCode"].as_i64().or(t.exit_code);
                    t.duration_ms = i["durationMs"].as_u64().or(t.duration_ms);
                    t.started_at_ms = i["startedAtMs"].as_u64().or(t.started_at_ms);
                    t.completed_at_ms = i["completedAtMs"].as_u64().or(t.completed_at_ms);
                    if let Some(value) = string(&i["server"]) {
                        t.server = Some(value);
                    }
                    if !i["arguments"].is_null() {
                        t.input = Some(i["arguments"].clone());
                    }
                    if kind == "commandExecution" {
                        if t.kind == ToolKind::Command {
                            t.input = Some(json!({"command":t.command,"cwd":t.cwd}));
                        }
                        // A compound command may include writes as well as reads.
                        // Use a specific label only for one classified operation.
                        if let Some([action]) = i["commandActions"].as_array().map(Vec::as_slice) {
                            let path = string(&action["path"]).or_else(|| string(&action["name"]));
                            match action["type"].as_str() {
                                Some("read") => {
                                    t.kind = ToolKind::Read;
                                    t.input = Some(json!({"file_path":path}));
                                }
                                Some("listFiles") => {
                                    t.kind = ToolKind::ListFiles;
                                    t.input = Some(json!({"path":path}));
                                }
                                Some("search") => {
                                    t.kind = ToolKind::Search;
                                    t.input = Some(json!({"query":action["query"],"path":path}));
                                }
                                _ => {}
                            }
                        }
                    }
                    if let Some(files) = i["changes"].as_array() {
                        t.files = files.iter().map(file_change).collect();
                    }
                    match kind {
                        "webSearch" => {
                            if let Some(results) = i["results"].as_array() {
                                t.output = results
                                    .iter()
                                    .map(|result| {
                                        let title = string(&result["title"]);
                                        let url = string(&result["url"]);
                                        let snippet = string(&result["snippet"])
                                            .or_else(|| string(&result["text"]));
                                        match (title, url, snippet) {
                                            (title, Some(url), text) => ContentBlock::Text {
                                                text: text.unwrap_or_default(),
                                                citations: vec![Citation {
                                                    title,
                                                    url: Some(url),
                                                    ..Default::default()
                                                }],
                                            },
                                            (title, None, text)
                                                if title.is_some() || text.is_some() =>
                                            {
                                                ContentBlock::text(
                                                    [title, text]
                                                        .into_iter()
                                                        .flatten()
                                                        .collect::<Vec<_>>()
                                                        .join("\n"),
                                                )
                                            }
                                            _ => ContentBlock::Unsupported {
                                                kind: "search result".into(),
                                            },
                                        }
                                    })
                                    .collect();
                            }
                        }
                        "mcpToolCall" if !i["result"].is_null() => {
                            let result = &i["result"];
                            let output = mcp_result_blocks(result);
                            if mcp_content_envelope(result) {
                                t.set_result_blocks(result, output);
                            } else {
                                t.output = output;
                            }
                        }
                        "dynamicToolCall" if !i["contentItems"].is_null() => {
                            t.set_result_blocks(&i["contentItems"], blocks(&i["contentItems"]));
                        }
                        "functionCallOutput" => {
                            t.set_result_blocks(&i["output"], blocks(&i["output"]));
                        }
                        "imageView" => {
                            if let Some(r) = resource(i) {
                                t.output = vec![ContentBlock::Image(r)];
                            }
                        }
                        "imageGeneration" => {
                            let source = if let Some(path) = string(&i["savedPath"]) {
                                Some(ResourceSource::Path(path))
                            } else if let Some(data) =
                                i["result"].as_str().filter(|data| !data.is_empty())
                            {
                                Some(ResourceSource::Inline {
                                    media_type: if data.starts_with("iVBOR") {
                                        "image/png"
                                    } else if data.starts_with("/9j/") {
                                        "image/jpeg"
                                    } else {
                                        "application/octet-stream"
                                    }
                                    .into(),
                                    data: data.into(),
                                })
                            } else {
                                string(&i["fileId"]).map(ResourceSource::Id)
                            };
                            if let Some(source) = source {
                                t.output = vec![ContentBlock::Image(Resource {
                                    source,
                                    name: None,
                                    media_type: None,
                                    inline_text: None,
                                })];
                            }
                            if !i["failure"].is_null() {
                                t.error = string(&i["failure"]["message"])
                                    .or_else(|| Some(i["failure"].to_string()));
                                t.status = ToolStatus::Failed;
                            }
                        }
                        _ => {}
                    }
                    if kind == "mcpToolCall"
                        && let Some(message) = &t.error
                        && !t.output.iter().any(|block| {
                            matches!(block, ContentBlock::Text { text, .. } if text == message)
                        })
                    {
                        t.output.push(ContentBlock::text(message));
                    }
                    self.push(s, Change::Tool(Box::new(t)), out);
                }
                if kind == "collabAgentToolCall" {
                    for id in i["receiverThreadIds"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        let mut task = self.task(s, id);
                        task.agent_id = Some(id.into());
                        task.parent_id = string(&i["senderThreadId"]);
                        task.tool_id = string(&i["id"]);
                        task.description = string(&i["prompt"]);
                        task.model = string(&i["model"]);
                        task.kind = string(&i["tool"]);
                        let a = &i["agentsStates"][id];
                        // A completed send/wait call need not have completed the task it addressed.
                        if let Some(status) = a["status"].as_str() {
                            task.state = task_state(status);
                        }
                        task.summary = string(&a["message"]);
                        self.push(s, Change::Task(Box::new(task)), out);
                    }
                }
                if kind == "subAgentActivity"
                    && let Some(id) = i["agentThreadId"].as_str()
                {
                    let mut t = self.task(s, id);
                    t.agent_id = Some(id.into());
                    t.title = string(&i["agentPath"]);
                    t.model = string(&i["model"]);
                    t.kind = string(&i["kind"]);
                    if let Some(status) = i["kind"].as_str() {
                        t.state = match status {
                            "interacted" => TaskState::Running,
                            known => task_state(known),
                        };
                    }
                    self.push(s, Change::Task(Box::new(t)), out);
                }
            }
            "item/mcpToolCall/progress" => {
                if let Some(id) = p["itemId"].as_str() {
                    let mut t = self.tool(s, id);
                    t.progress = Some(Progress {
                        message: string(&p["message"]),
                        current: p["progress"].as_f64(),
                        total: p["total"].as_f64(),
                        elapsed_ms: None,
                    });
                    self.push(s, Change::Tool(Box::new(t)), out);
                }
            }
            "item/fileChange/patchUpdated" => {
                if let Some(id) = p["itemId"].as_str() {
                    let mut t = self.tool(s, id);
                    if let Some(a) = p["changes"].as_array() {
                        t.files = a.iter().map(file_change).collect();
                    }
                    self.push(s, Change::Tool(Box::new(t)), out);
                }
            }
            "turn/diff/updated" => self.push(
                s,
                Change::Diff {
                    id: p["turnId"].as_str().unwrap_or("turn").into(),
                    diff: p["diff"].as_str().unwrap_or("").into(),
                    files: vec![],
                },
                out,
            ),
            "turn/plan/updated" => {
                let mut plan = self.plan(s, p["turnId"].as_str().unwrap_or("plan"));
                plan.kind = Some(PlanKind::Checklist);
                plan.explanation = string(&p["explanation"]);
                self.push(s, Change::Plan(plan), out);
            }
            "thread/tokenUsage/updated" => {
                for (field, range, id) in [
                    ("total", UsageScope::Session, "session"),
                    ("last", UsageScope::LastRequest, "last_request"),
                ] {
                    let v = &p["tokenUsage"][field];
                    if !v.is_object() {
                        continue;
                    }
                    let mut u = usage_view(
                        format!(
                            "{id}:{}",
                            if field == "last" {
                                s.turn_id.as_deref().unwrap_or("")
                            } else {
                                ""
                            }
                        ),
                        range,
                        v,
                    );
                    u.context_window = p["tokenUsage"]["modelContextWindow"].as_u64();
                    self.push(s, Change::Usage(u), out);
                }
            }
            "item/autoApprovalReview/started" | "item/autoApprovalReview/completed" => {
                let Some(activity) = permission_review(p, w.name.ends_with("/completed")) else {
                    return;
                };
                // A replayed start must not turn a published decision back into a pending review.
                if activity.state == TaskState::Running
                    && self.state.activities.iter().any(|existing| {
                        existing.scope.same_owner(s)
                            && existing.value.id == activity.id
                            && existing.value.state != TaskState::Running
                    })
                {
                    return;
                }
                self.push(s, Change::Activity(activity), out);
            }
            "autoApprovalReview/strictReviewRequired" => {
                if let Some(turn) = p["turnId"].as_str() {
                    self.push(
                        s,
                        Change::Activity(Activity {
                            id: format!("strict-review:{turn}"),
                            kind: "approvalReview".into(),
                            title: "已启用严格审查".into(),
                            state: TaskState::Completed,
                            detail: None,
                            progress: None,
                        }),
                        out,
                    );
                }
            }
            "hook/started" | "hook/completed" => {
                let h = &p["run"];
                self.push(
                    s,
                    Change::Activity(Activity {
                        id: h["id"].as_str().unwrap_or("hook").into(),
                        kind: "hook".into(),
                        title: h["name"]
                            .as_str()
                            .or(h["eventName"].as_str())
                            .unwrap_or("Hook")
                            .into(),
                        state: if w.name.ends_with("started") {
                            TaskState::Running
                        } else {
                            task_state(h["status"].as_str().unwrap_or("completed"))
                        },
                        detail: string(&h["statusMessage"]).or_else(|| {
                            h["entries"].as_array().map(|a| {
                                a.iter()
                                    .filter_map(|v| v["text"].as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                        }),
                        progress: Some(Progress {
                            elapsed_ms: h["durationMs"].as_u64(),
                            ..Default::default()
                        }),
                    }),
                    out,
                );
            }
            "account/rateLimits/updated" => {
                let limits = limits::codex_windows(&p["rateLimits"], None);
                self.push(s, Change::RateLimits(limits), out);
            }
            _ => {}
        }
    }
}
fn permission_review(p: &Value, completed: bool) -> Option<Activity> {
    let id = p["reviewId"].as_str().filter(|id| !id.is_empty())?;
    let review = &p["review"];
    let action = &p["action"];
    let title = match action["type"].as_str() {
        Some("command" | "execve" | "writeStdin") => "审查命令权限",
        Some("applyPatch") => "审查文件修改权限",
        Some("networkAccess") => "审查网络访问权限",
        Some("mcpToolCall") => "审查工具权限",
        _ => "审查操作权限",
    };
    let (state, outcome) = match review["status"].as_str() {
        Some("approved") => (TaskState::Completed, Some("已允许")),
        Some("denied") => (TaskState::Blocked, Some("已拒绝")),
        Some("timedOut") => (TaskState::Failed, Some("审查超时")),
        Some("aborted") => (TaskState::Stopped, Some("审查已取消")),
        _ if completed => (TaskState::Completed, None),
        _ => (TaskState::Running, None),
    };
    let risk = match review["riskLevel"].as_str() {
        Some("low") => Some("低风险"),
        Some("medium") => Some("中等风险"),
        Some("high") => Some("高风险"),
        Some("critical") => Some("严重风险"),
        _ => None,
    };
    let heading = [outcome, risk]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    let rationale = review["rationale"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let detail = [(!heading.is_empty()).then_some(heading.as_str()), rationale]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n\n");
    let elapsed = p["completedAtMs"]
        .as_u64()
        .and_then(|end| end.checked_sub(p["startedAtMs"].as_u64()?));
    Some(Activity {
        id: format!("approval-review:{id}"),
        kind: "approvalReview".into(),
        title: title.into(),
        state,
        detail: (!detail.is_empty()).then_some(detail),
        progress: elapsed.map(|ms| Progress {
            elapsed_ms: Some(ms),
            ..Default::default()
        }),
    })
}
fn file_change(v: &Value) -> FileChange {
    let moved = string(&v["kind"]["move_path"]);
    let path = v["path"].as_str().unwrap_or("").to_owned();
    let mut file = FileChange {
        path: moved.clone().unwrap_or(path.clone()),
        old_path: moved.map(|_| path),
        kind: match v["kind"]["type"].as_str() {
            Some("add") => FileChangeKind::Add,
            Some("delete") => FileChangeKind::Delete,
            Some("update") if !v["kind"]["move_path"].is_null() => FileChangeKind::Move,
            Some("update") => FileChangeKind::Update,
            _ => FileChangeKind::Unknown,
        },
        diff: string(&v["diff"]),
        before: None,
        after: None,
    };
    match file.kind {
        FileChangeKind::Add => file.after = file.diff.take(),
        FileChangeKind::Delete => file.before = file.diff.take(),
        _ => {}
    }
    file
}
